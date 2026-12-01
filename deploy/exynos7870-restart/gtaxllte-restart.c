// SPDX-License-Identifier: GPL-2.0-only
#define pr_fmt(fmt) KBUILD_MODNAME ": " fmt

#include <linux/mfd/syscon.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/reboot.h>
#include <linux/regmap.h>

#define EXYNOS_PMU_INFORM2 0x0808
#define SEC_POWER_RESET 0x12345678

static struct regmap *pmu;

static int gtaxllte_prepare_restart(struct notifier_block *notifier,
				   unsigned long event, void *reason)
{
	int ret;

	if (event != SYS_RESTART)
		return NOTIFY_DONE;

	/* Samsung's bootloader uses INFORM2 to distinguish restart from charging. */
	ret = regmap_write(pmu, EXYNOS_PMU_INFORM2, SEC_POWER_RESET);
	if (ret)
		pr_err("failed to set the bootloader restart flag: %d\n", ret);

	return NOTIFY_DONE;
}

static struct notifier_block restart_notifier = {
	.notifier_call = gtaxllte_prepare_restart,
};

static int __init gtaxllte_restart_init(void)
{
	if (!of_machine_is_compatible("samsung,gtaxllte"))
		return -ENODEV;

	pmu = syscon_regmap_lookup_by_compatible("samsung,exynos7870-pmu");
	if (IS_ERR(pmu))
		return PTR_ERR(pmu);

	return register_reboot_notifier(&restart_notifier);
}

static void __exit gtaxllte_restart_exit(void)
{
	unregister_reboot_notifier(&restart_notifier);
}

module_init(gtaxllte_restart_init);
module_exit(gtaxllte_restart_exit);
MODULE_DESCRIPTION("Samsung Galaxy Tab A SM-T585 bootloader restart flag");
MODULE_LICENSE("GPL");
