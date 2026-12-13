// SPDX-License-Identifier: GPL-2.0-only
/* SM-T585 simplefb companion. Keep the bootloader mode and the shared
 * DISPAUD clock domain intact so audio and DSI commands stay available. */
#include <linux/iopoll.h>
#include <linux/mmc/host.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/platform_device.h>

#define VIDCON0 0
#define ENVID_F BIT(0)
#define ENVID BIT(1)
#define RUNNING BIT(2)
#define UPDATE 0x710
#define STANDALONE BIT(0)

static void __iomem *decon;
static struct mmc_host *slot;
static bool paused, stopped;

static int scanout(bool enable)
{
	u32 val = readl(decon + VIDCON0);

	if (!enable && (val & (ENVID | ENVID_F)) != (ENVID | ENVID_F))
		return -EBUSY;
	/* Request a frame-boundary stop. No reset, so timing and windows survive. */
	writel(enable ? val | ENVID | ENVID_F : val & ~ENVID_F, decon + VIDCON0);
	writel(STANDALONE, decon + UPDATE);
	return readl_poll_timeout(decon + VIDCON0, val,
				 !!(val & RUNNING) == enable, 500, 100000);
}

static int display_set(const char *s, const struct kernel_param *kp)
{
	bool off;
	int ret = kstrtobool(s, &off);

	if (ret || off == stopped)
		return ret;
	if (!decon)
		return -ENODEV;
	ret = scanout(!off);
	if (ret) {
		if (off && ret == -ETIMEDOUT)
			scanout(true);
		return ret;
	}
	stopped = off;
	return 0;
}

static int slot_set(const char *s, const struct kernel_param *kp)
{
	bool off;
	int ret = kstrtobool(s, &off);

	if (ret || (!off && !paused))
		return ret;
	if (!slot)
		return -ENODEV;
	if (off) {
		/* Drain a probe already in flight before checking for a card. */
		cancel_delayed_work_sync(&slot->detect);
		if (slot->card || slot->bus_ops) {
			paused = false;
			mmc_detect_change(slot, 0);
			return -EBUSY;
		}
	} else {
		mmc_detect_change(slot, 0);
	}
	paused = off;
	return 0;
}

static const struct kernel_param_ops display_ops = {
	.set = display_set, .get = param_get_bool,
};
static const struct kernel_param_ops slot_ops = {
	.set = slot_set, .get = param_get_bool,
};
module_param_cb(display_off, &display_ops, &stopped, 0600);
module_param_cb(slot_paused, &slot_ops, &paused, 0600);

static int __init idle_init(void)
{
	struct device *parent, *child;
	struct device_node *fb;

	if (!of_device_is_compatible(of_root, "samsung,gtaxllte"))
		return -ENODEV;
	fb = of_find_node_by_path("/chosen/framebuffer@67000000");
	if (!fb || !of_device_is_compatible(fb, "simple-framebuffer")) {
		of_node_put(fb);
		return -ENODEV;
	}
	of_node_put(fb);
	decon = ioremap(0x14830000, SZ_4K);
	if (!decon)
		return -ENOMEM;
	pr_info("gtaxllte-idle: VIDCON0=%#x UPDATE=%#x\n",
		readl(decon + VIDCON0), readl(decon + UPDATE));
	parent = bus_find_device_by_name(&platform_bus_type, NULL, "13560000.mmc");
	if (parent) {
		child = device_find_child_by_name(parent, "mmc2");
		put_device(parent);
		if (child) {
			slot = container_of(child, struct mmc_host, class_dev);
			if (!(slot->caps & MMC_CAP_NEEDS_POLL) ||
			    !mmc_card_is_removable(slot)) {
				put_device(child);
				slot = NULL;
			}
		}
	}
	return 0;
}

static void __exit idle_exit(void)
{
	if (paused)
		mmc_detect_change(slot, 0);
	if (slot)
		put_device(mmc_classdev(slot));
	if (stopped)
		scanout(true);
	iounmap(decon);
}
module_init(idle_init);
module_exit(idle_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("SM-T585 simplefb scanout and empty SD slot idle controls");
