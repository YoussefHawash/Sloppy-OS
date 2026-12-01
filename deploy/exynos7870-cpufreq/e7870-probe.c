// SPDX-License-Identifier: GPL-2.0
/*
 * Read-only probe for the Exynos 7870 CPU clock/voltage state: dumps the CPU
 * cluster CMU registers, the SRAM EMA registers, the BUCK1 (CPU rail) setting and
 * the ASV eFuse words. Changes nothing and refuses to stay loaded.
 * Run it pinned to a cluster-1 core (taskset -c 4 insmod ...).
 */
#include <linux/module.h>
#include <linux/io.h>
#include <linux/of.h>
#include <linux/i2c.h>
#include <linux/regmap.h>
#include <linux/arm-smccc.h>
#include <linux/mfd/samsung/s2mpu05.h>

static void dump(const char *name, phys_addr_t base, const u32 *offs, int n)
{
	void __iomem *b = ioremap(base, 0x1000);
	int i;

	if (!b) {
		pr_info("e7870-probe: %s: ioremap failed\n", name);
		return;
	}
	for (i = 0; i < n; i++)
		pr_info("e7870-probe: %s +0x%03x = 0x%08x\n", name, offs[i], readl(b + offs[i]));
	iounmap(b);
}

static int __init e7870_probe_init(void)
{
	static const u32 cmu[] = { 0x000, 0x100, 0x104, 0x200, 0x204, 0x208, 0x400, 0x404, 0x408,
				   0x40c, 0x410, 0x414, 0x418, 0x41c, 0x420, 0x424, 0x600, 0x604,
				   0x608 };
	static const u32 mif[] = { 0x458, 0x45c, 0x858, 0x85c };
	static const u32 ema[] = { 0x330 };
	struct device_node *np;
	struct i2c_client *pmic;
	struct regmap *map;
	unsigned int v, i;

	pr_info("e7870-probe: running on cpu %d\n", raw_smp_processor_id());
	dump("cmu_cpucl0", 0x10900000, cmu, ARRAY_SIZE(cmu));
	dump("cmu_cpucl1", 0x10800000, cmu, ARRAY_SIZE(cmu));
	dump("cmu_mif", 0x10460000, mif, ARRAY_SIZE(mif));
	dump("sysreg_cpucl0", 0x10910000, ema, ARRAY_SIZE(ema));
	dump("sysreg_cpucl1", 0x10810000, ema, ARRAY_SIZE(ema));

	np = of_find_compatible_node(NULL, NULL, "samsung,s2mpu05-pmic");
	pmic = np ? i2c_find_device_by_fwnode(of_fwnode_handle(np)) : NULL;
	of_node_put(np);
	map = pmic ? dev_get_regmap(&pmic->dev, NULL) : NULL;
	if (map) {
		static const struct { const char *n; unsigned int r; } regs[] = {
			{ "B1CTRL1", S2MPU05_REG_B1CTRL1 }, { "B1CTRL2", S2MPU05_REG_B1CTRL2 },
			{ "B2CTRL1", S2MPU05_REG_B2CTRL1 }, { "B2CTRL2", S2MPU05_REG_B2CTRL2 },
			{ "B3CTRL1", S2MPU05_REG_B3CTRL1 }, { "B3CTRL2", S2MPU05_REG_B3CTRL2 },
		};
		for (i = 0; i < ARRAY_SIZE(regs); i++) {
			if (regmap_read(map, regs[i].r, &v))
				pr_info("e7870-probe: pmic %s read failed\n", regs[i].n);
			else
				pr_info("e7870-probe: pmic %s (0x%02x) = 0x%02x\n", regs[i].n, regs[i].r, v);
		}
	} else {
		pr_info("e7870-probe: PMIC regmap not found\n");
	}
	if (pmic)
		put_device(&pmic->dev);

	/* ASV fuses: Samsung's SMC_CMD_REG (-101) with SMC_REG_ID_SFR_R(addr). */
	for (i = 0; i < 8; i++) {
		struct arm_smccc_res res;
		unsigned long addr = 0x100D9000 + 4 * i;

		arm_smccc_smc((unsigned long)-101, (3UL << 30) | (addr >> 2), 0, 0, 0, 0, 0, 0, &res);
		pr_info("e7870-probe: asv[%u] @0x%lx: a0=0x%lx a1=0x%lx a2=0x%lx a3=0x%lx\n",
			i, addr, res.a0, res.a1, res.a2, res.a3);
	}
	return -ENODEV;	/* never stay loaded */
}
module_init(e7870_probe_init);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("Exynos 7870 CPU clock/voltage read-only probe");
