// SPDX-License-Identifier: GPL-2.0
/*
 * e7870-cpufreq: CPU clock speed for the Samsung SM-T585 (Exynos 7870) on a
 * mainline kernel without a cpufreq driver for it (CONFIG_CPU_FREQ is off).
 *
 * The bootloader leaves both CPU clusters at 902.2 MHz with BUCK1 (the CPU rail,
 * both clusters) at 700 mV, and nothing changes that afterwards. This module
 * moves both clusters between a few of Samsung's own levels, in the stock
 * kernel's order (pwrcal dfs "transition" + exynos-mp-cpufreq):
 *   up:   SRAM EMA for the new voltage, raise BUCK1, then the clocks
 *   down: the clocks, lower BUCK1, then the EMA
 * A cluster's PLL is retuned while the cluster runs from its 800 MHz switch clock
 * (BUS_PLL / 2 from CMU_MIF), on a core of that cluster.
 *
 * The numbers come from the stock bootloader (T585XXU7CUH1, ECT "PARA1001" in
 * sboot.bin): PLL P/M/S per level (ECT PLL block, pll141xx), HPM divider per level
 * (ECT DVFS block), and the voltage from ASV table 5, group 9, which is what this
 * chip's eFuses (0x100D9000, read through the EL3 monitor) select, plus margin_uv.
 * The module checks those fuses and the boot state and refuses to load if either
 * differs from what the numbers were taken for.
 *
 *   echo 1586000 > /sys/module/e7870_cpufreq/parameters/khz    # highest level <= value
 *
 * Unloading the module returns to the boot state; so does a reboot (the bootloader
 * sets the clocks again, and the module puts BUCK1 back to 700 mV when it loads). While above the
 * boot level, the "tablet-soc" thermal zone is checked every 2 s: from hot_mc on
 * the speed steps down, below cool_mc it may go back up.
 */
#include <linux/arm-smccc.h>
#include <linux/cpu.h>
#include <linux/cpumask.h>
#include <linux/delay.h>
#include <linux/i2c.h>
#include <linux/io.h>
#include <linux/iopoll.h>
#include <linux/mfd/samsung/s2mpu05.h>
#include <linux/module.h>
#include <linux/moduleparam.h>
#include <linux/mutex.h>
#include <linux/of.h>
#include <linux/regmap.h>
#include <linux/thermal.h>
#include <linux/workqueue.h>

#define CMU_CPUCL0	0x10900000
#define CMU_CPUCL1	0x10800000
#define CMU_MIF		0x10460000
#define SYSREG_CPUCL0	0x10910000
#define SYSREG_CPUCL1	0x10810000
#define ASV_FUSE	0x100D9000

/* CMU_CPUCLx */
#define PLL_LOCK		0x000
#define PLL_CON0		0x100
#define  PLL_ENABLE		BIT(31)
#define  PLL_LOCKED		BIT(29)
#define  PLL_PMS_MASK		((0x3ff << 16) | (0x3f << 8) | 0x7)
#define MUX_SWITCH_USER		0x204	/* 0: OSCCLK, 1: switch clock from CMU_MIF */
#define MUX_CLK_CPU		0x208	/* 0: the cluster PLL, 1: the switch clock */
#define DIV_HPM			0x420
#define STAT_SWITCH_USER	0x604
#define STAT_CLK_CPU		0x608
#define MUX_SEL			BIT(12)
#define DIV_BUSY		BIT(25)
/* CMU_MIF: gate of each cluster's switch clock */
#define MIF_SWITCH_GATE(c)	(0x858 + 4 * (c))
/* SYSREG_CPUCLx: SRAM extra margin; Samsung's values below and from 950 mV */
#define EMA_CON			0x330
#define EMA_LOW			0x12492
#define EMA_HIGH		0x1B6D2
#define EMA_HIGH_UV		950000

/* S2MPU05 BUCK1 */
#define BUCK1_MIN_UV	400000
#define BUCK1_STEP_UV	6250
#define BUCK1_BOOT_SEL	0x30		/* 700 mV, set by the bootloader */
#define BUCK1_MAX_UV	1100000		/* never above this */
#define BUCK1_RAMP_UV_US 12000

struct level {
	u32 khz;
	u16 p, m;
	u8 s, hpm;
	u32 uv;		/* ASV table 5, group 9 */
};

static const struct level levels[] = {
	{  546000, 3, 126, 1, 2, 606250 },
	{  756600, 5, 291, 1, 2, 668750 },
	{  902200, 5, 347, 1, 3, 706250 },
	{ 1144000, 3, 132, 0, 3, 793750 },
	{ 1352000, 3, 156, 0, 3, 868750 },
	{ 1482000, 3, 171, 0, 3, 925000 },
	{ 1586000, 3, 183, 0, 4, 975000 },
};
#define BOOT	2
#define TOP	(ARRAY_SIZE(levels) - 1)

static void __iomem *cmu[2], *sysreg[2], *mif;
static struct i2c_client *pmic_client;
static struct regmap *pmic;
static struct thermal_zone_device *tz;
static DEFINE_MUTEX(lock);
static bool ready;
static int cur = BOOT;		/* what the clusters run at */
static int want = BOOT;		/* what was asked for through `khz` */
static int cap = TOP;		/* thermal limit */

static unsigned int margin_uv = 12500;
module_param(margin_uv, uint, 0444);
MODULE_PARM_DESC(margin_uv, "Added to Samsung's voltage for each level (uV)");
static char *tz_name = "tablet-soc";
module_param(tz_name, charp, 0444);
static unsigned int hot_mc = 85000;
module_param(hot_mc, uint, 0644);
MODULE_PARM_DESC(hot_mc, "Step the speed down from this temperature (millidegrees C)");
static unsigned int cool_mc = 75000;
module_param(cool_mc, uint, 0644);
MODULE_PARM_DESC(cool_mc, "Allow full speed again below this temperature");

static unsigned int level_sel(int i)
{
	return DIV_ROUND_UP(levels[i].uv + margin_uv - BUCK1_MIN_UV, BUCK1_STEP_UV);
}

static unsigned int sel_uv(unsigned int sel)
{
	return BUCK1_MIN_UV + sel * BUCK1_STEP_UV;
}

/* ---- jobs that run on a core of the cluster they touch ---- */

static int cluster_cpu(int c)
{
	int cpu;

	for (cpu = 4 * c; cpu < 4 * c + 4; cpu++)
		if (cpu_online(cpu))
			return cpu;
	return -1;
}

static int mux_set(void __iomem *b, u32 con, u32 stat, int src)
{
	u32 v = readl(b + con);

	writel(src ? v | MUX_SEL : v & ~MUX_SEL, b + con);
	return readl_poll_timeout_atomic(b + stat, v, ((v >> 12) & 3) == (1U << src), 1, 1000);
}

struct clock_job {
	int c;
	const struct level *l;
};

static long clock_job(void *arg)
{
	struct clock_job *j = arg;
	void __iomem *b = cmu[j->c];
	const struct level *l = j->l;
	unsigned long flags;
	u32 con0, v;
	int ret;

	local_irq_save(flags);
	writel(readl(mif + MIF_SWITCH_GATE(j->c)) | 1, mif + MIF_SWITCH_GATE(j->c));
	ret = mux_set(b, MUX_SWITCH_USER, STAT_SWITCH_USER, 1);
	if (ret)
		goto restore_user;
	ret = mux_set(b, MUX_CLK_CPU, STAT_CLK_CPU, 1);
	if (ret) {
		/* Make sure the cluster is back on its PLL before the switch source goes. */
		mux_set(b, MUX_CLK_CPU, STAT_CLK_CPU, 0);
		goto restore_user;
	}

	/* The cluster runs from the 800 MHz switch clock: retune its PLL. */
	writel(l->p * 150, b + PLL_LOCK);
	con0 = readl(b + PLL_CON0);
	con0 &= ~(PLL_PMS_MASK | BIT(26));
	con0 |= (l->m << 16) | (l->p << 8) | l->s | BIT(5);
	writel(con0, b + PLL_CON0);
	/* Lock time is p * 150 reference (26 MHz) cycles; wait it out, then check. */
	udelay(DIV_ROUND_UP(l->p * 150, 26) + 2);
	ret = readl_poll_timeout_atomic(b + PLL_CON0, v, v & PLL_LOCKED, 1, 2000);
	if (ret) {
		/* Stay on the switch clock rather than run from an unlocked PLL. */
		local_irq_restore(flags);
		pr_err("e7870-cpufreq: cluster %d PLL did not lock (con0 0x%08x), left at 800 MHz\n", j->c, v);
		return ret;
	}
	writel((readl(b + DIV_HPM) & ~0x7) | l->hpm, b + DIV_HPM);
	ret = readl_poll_timeout_atomic(b + DIV_HPM, v, !(v & DIV_BUSY), 1, 1000);
	if (!ret)
		ret = mux_set(b, MUX_CLK_CPU, STAT_CLK_CPU, 0);
	if (ret) {
		local_irq_restore(flags);
		pr_err("e7870-cpufreq: cluster %d: switching back to its PLL failed\n", j->c);
		return ret;
	}
restore_user:
	mux_set(b, MUX_SWITCH_USER, STAT_SWITCH_USER, 0);
	local_irq_restore(flags);
	return ret;
}

static long ema_job(void *arg)
{
	struct clock_job *j = arg;

	writel(j->l ? EMA_HIGH : EMA_LOW, sysreg[j->c] + EMA_CON);
	return 0;
}

/* Run `fn` for both clusters, each on one of its own cores. */
static int each_cluster(long (*fn)(void *), const struct level *l)
{
	int c, ret;

	for (c = 0; c < 2; c++) {
		struct clock_job j = { .c = c, .l = l };
		int cpu = cluster_cpu(c);

		if (cpu < 0)
			return -ENODEV;
		ret = work_on_cpu(cpu, fn, &j);
		if (ret)
			return ret;
	}
	return 0;
}

/* ---- the CPU rail ---- */

static int buck1_set(unsigned int sel)
{
	unsigned int old, now;
	int ret;

	if (sel_uv(sel) > BUCK1_MAX_UV)
		return -EINVAL;
	ret = regmap_read(pmic, S2MPU05_REG_B1CTRL2, &old);
	if (ret)
		return ret;
	ret = regmap_write(pmic, S2MPU05_REG_B1CTRL2, sel);
	if (ret)
		return ret;
	if (sel > old) {
		unsigned int us = DIV_ROUND_UP((sel - old) * BUCK1_STEP_UV, BUCK1_RAMP_UV_US);

		usleep_range(us + 100, us + 200);
	}
	ret = regmap_read(pmic, S2MPU05_REG_B1CTRL2, &now);
	if (!ret && now != sel)
		ret = -EIO;
	return ret;
}

/* ---- levels ---- */

static int go(int to, unsigned int sel)
{
	unsigned int uv = sel_uv(sel), old;
	const struct level *ema = uv >= EMA_HIGH_UV ? &levels[to] : NULL;
	int ret;

	ret = regmap_read(pmic, S2MPU05_REG_B1CTRL2, &old);
	if (ret)
		return ret;
	if (to == cur && sel == old)
		return 0;
	cpus_read_lock();
	if (sel > old) {
		/* More voltage first (and the SRAM margin for it), then faster clocks. */
		ret = each_cluster(ema_job, ema);
		if (!ret)
			ret = buck1_set(sel);
		if (!ret && to != cur)
			ret = each_cluster(clock_job, &levels[to]);
	} else {
		/* Slower clocks first, then less voltage, then the SRAM margin for it. */
		if (to != cur)
			ret = each_cluster(clock_job, &levels[to]);
		if (!ret)
			ret = buck1_set(sel);
		if (!ret)
			ret = each_cluster(ema_job, ema);
	}
	cpus_read_unlock();
	if (ret) {
		pr_err("e7870-cpufreq: %u kHz -> %u kHz at %u uV failed (%d)\n", levels[cur].khz, levels[to].khz, uv, ret);
		return ret;
	}
	pr_info("e7870-cpufreq: %u kHz at %u uV\n", levels[to].khz, uv);
	cur = to;
	return 0;
}

static void thermal_fn(struct work_struct *w);
static DECLARE_DELAYED_WORK(thermal_work, thermal_fn);

/* With `lock` held: move to min(want, cap). */
static int apply(void)
{
	int to = min(want, cap);
	int ret = to == cur ? 0 : go(to, level_sel(to));

	if (tz && want > BOOT)
		mod_delayed_work(system_wq, &thermal_work, 2 * HZ);
	return ret;
}

static void thermal_fn(struct work_struct *w)
{
	int t;

	mutex_lock(&lock);
	if (!thermal_zone_get_temp(tz, &t)) {
		if (t >= hot_mc && cap > BOOT) {
			cap = max(BOOT, min(cap, cur) - 1);
			pr_warn("e7870-cpufreq: %d mC, limiting to %u kHz\n", t, levels[cap].khz);
		} else if (t < cool_mc && cap < (int)TOP) {
			cap = TOP;
			pr_info("e7870-cpufreq: %d mC, limit lifted\n", t);
		}
		apply();
	}
	if (want > BOOT || cap < (int)TOP)
		mod_delayed_work(system_wq, &thermal_work, 2 * HZ);
	mutex_unlock(&lock);
}

static int khz_set(const char *val, const struct kernel_param *kp)
{
	unsigned int khz;
	int i, ret;

	ret = kstrtouint(val, 0, &khz);
	if (ret)
		return ret;
	for (i = TOP; i > 0 && levels[i].khz > khz; i--)
		;
	mutex_lock(&lock);
	want = i;
	ret = ready ? apply() : 0;
	mutex_unlock(&lock);
	return ret;
}

static int khz_get(char *buf, const struct kernel_param *kp)
{
	return scnprintf(buf, PAGE_SIZE, "%u\n", levels[cur].khz);
}

static const struct kernel_param_ops khz_ops = { .set = khz_set, .get = khz_get };
module_param_cb(khz, &khz_ops, NULL, 0664);
MODULE_PARM_DESC(khz, "CPU speed: the highest level not above this (kHz)");

/* Back to exactly what the bootloader set. */
static void to_boot_state(void)
{
	mutex_lock(&lock);
	want = BOOT;
	go(BOOT, BUCK1_BOOT_SEL);
	mutex_unlock(&lock);
}

/* ---- checks ---- */

static unsigned long fuse(int i)
{
	struct arm_smccc_res res;

	/* Samsung's SMC_CMD_REG (-101), SMC_REG_ID_SFR_R(addr); the value comes back in a2. */
	arm_smccc_smc((unsigned long)-101, (3UL << 30) | ((ASV_FUSE + 4 * i) >> 2), 0, 0, 0, 0, 0, 0, &res);
	return res.a0 ? ~0UL : res.a2;
}

static long check_job(void *arg)
{
	struct clock_job *j = arg;
	void __iomem *b = cmu[j->c];
	const struct level *l = &levels[BOOT];
	u32 con0 = readl(b + PLL_CON0);
	u32 want_pms = (l->m << 16) | (l->p << 8) | l->s;

	if ((con0 & (PLL_ENABLE | PLL_LOCKED)) != (PLL_ENABLE | PLL_LOCKED) ||
	    (con0 & PLL_PMS_MASK) != want_pms || (readl(b + MUX_CLK_CPU) & MUX_SEL) ||
	    (readl(b + DIV_HPM) & 0x7) != l->hpm) {
		pr_err("e7870-cpufreq: cluster %d is not in the boot state (con0 0x%08x)\n", j->c, con0);
		return -ENODEV;
	}
	return 0;
}

static void unmap(void)
{
	int c;

	for (c = 0; c < 2; c++) {
		if (cmu[c])
			iounmap(cmu[c]);
		if (sysreg[c])
			iounmap(sysreg[c]);
	}
	if (mif)
		iounmap(mif);
	if (pmic_client)
		put_device(&pmic_client->dev);
}

static int __init e7870_cpufreq_init(void)
{
	unsigned long f0 = fuse(0), f3 = fuse(3), f4 = fuse(4);
	struct device_node *np;
	unsigned int sel;
	int ret;

	/* cpucl0/cpucl1: group 9, no modified group, no SSA; table 5, fused; no EMA fuse. */
	if (f0 != 0x00090009 || (f3 & 0xff) != 0x85 || ((f4 >> 20) & 0x3f)) {
		pr_err("e7870-cpufreq: unexpected ASV fuses 0x%lx 0x%lx 0x%lx; the voltages here are for table 5 group 9\n",
		       f0, f3, f4);
		return -ENODEV;
	}

	cmu[0] = ioremap(CMU_CPUCL0, 0x1000);
	cmu[1] = ioremap(CMU_CPUCL1, 0x1000);
	sysreg[0] = ioremap(SYSREG_CPUCL0, 0x1000);
	sysreg[1] = ioremap(SYSREG_CPUCL1, 0x1000);
	mif = ioremap(CMU_MIF, 0x1000);
	np = of_find_compatible_node(NULL, NULL, "samsung,s2mpu05-pmic");
	pmic_client = np ? i2c_find_device_by_fwnode(of_fwnode_handle(np)) : NULL;
	of_node_put(np);
	pmic = pmic_client ? dev_get_regmap(&pmic_client->dev, NULL) : NULL;
	ret = -ENODEV;
	if (!cmu[0] || !cmu[1] || !sysreg[0] || !sysreg[1] || !mif || !pmic)
		goto fail;

	/* 700 mV from the bootloader, or a level of ours kept over a warm reboot. */
	ret = regmap_read(pmic, S2MPU05_REG_B1CTRL2, &sel);
	if (ret || sel < BUCK1_BOOT_SEL || sel > level_sel(TOP)) {
		pr_err("e7870-cpufreq: BUCK1 is 0x%x, expected 0x%x..0x%x\n", sel, BUCK1_BOOT_SEL, level_sel(TOP));
		ret = -ENODEV;
		goto fail;
	}
	cpus_read_lock();
	ret = each_cluster(check_job, NULL);
	cpus_read_unlock();
	if (ret)
		goto fail;

	tz = thermal_zone_get_zone_by_name(tz_name);
	if (IS_ERR(tz)) {
		pr_warn("e7870-cpufreq: no thermal zone \"%s\", no thermal limit\n", tz_name);
		tz = NULL;
	}
	mutex_lock(&lock);
	ready = true;
	if (sel != BUCK1_BOOT_SEL)
		go(BOOT, BUCK1_BOOT_SEL);
	ret = apply();
	mutex_unlock(&lock);
	pr_info("e7870-cpufreq: ready at %u kHz\n", levels[cur].khz);
	return 0;

fail:
	unmap();
	return ret;
}

static void __exit e7870_cpufreq_exit(void)
{
	to_boot_state();
	cancel_delayed_work_sync(&thermal_work);
	unmap();
}

module_init(e7870_cpufreq_init);
module_exit(e7870_cpufreq_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("Exynos 7870 (SM-T585) CPU speed levels without cpufreq");
