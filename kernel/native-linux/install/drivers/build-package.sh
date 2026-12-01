#!/bin/sh
# gtaxllte-drivers: v2 kernel modules and Bluetooth firmware for the SM-T585.
set -eu
cd "$(dirname "$0")"
v2=../../hardware/v2
kver=6.18.65
for m in $v2/sm5703-fuelgauge.ko $v2/sm5703-charger.ko $v2/gtaxllte-backlight.ko $v2/obj/drivers/extcon/extcon-sm5502.ko; do
    test "$(modinfo -F vermagic "$m" | cut -d ' ' -f 1)" = "$kver"
done
(cd $v2/bt-firmware && sha256sum -c SHA256SUMS)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/DEBIAN"
cat >"$stage/DEBIAN/control" <<'CONTROL'
Package: gtaxllte-drivers
Version: 1.9
Architecture: arm64
Maintainer: SM-T585 local build <root@localhost>
Depends: kmod, bluez, bsdutils
Section: kernel
Priority: optional
Description: SM-T585 battery, charger, cable detection and backlight drivers
 Out-of-tree modules for this project's Linux 6.18.65 v2 kernel: SM5703 fuel
 gauge (read-only), SM5703 charger with the stock charging and temperature
 limits and the vibration-motor LDO, SM5703 MUIC cable detection and the
 HX8279D DSI backlight. Also installs the stock QCA9377 Bluetooth firmware.
CONTROL
dst=$stage/usr/lib/modules/$kver/updates/gtaxllte
install -D -m 0644 $v2/sm5703-fuelgauge.ko "$dst/sm5703-fuelgauge.ko"
install -D -m 0644 $v2/sm5703-charger.ko "$dst/sm5703-charger.ko"
install -D -m 0644 $v2/gtaxllte-backlight.ko "$dst/gtaxllte-backlight.ko"
install -D -m 0644 $v2/obj/drivers/extcon/extcon-sm5502.ko "$dst/extcon-sm5502.ko"
install -d "$stage/usr/lib/modules-load.d"
printf 'extcon-sm5502\nsm5703-fuelgauge\nsm5703-charger\ngtaxllte-backlight\n' >"$stage/usr/lib/modules-load.d/gtaxllte.conf"
install -D -m 0644 $v2/bt-firmware/rampatch_tlv_tf_1.1.tlv "$stage/usr/lib/firmware/qca/rampatch_00230302.bin"
install -D -m 0644 $v2/bt-firmware/nvm_tlv_tf_1.1.bin "$stage/usr/lib/firmware/qca/nvm_00230302.bin"
install -D -m 0755 src/gtaxllte-bt-address "$stage/usr/libexec/gtaxllte-bt-address"
install -D -m 0644 src/gtaxllte-bt-address.service "$stage/usr/lib/systemd/system/gtaxllte-bt-address.service"
install -D -m 0644 src/10-gtaxllte-console.conf "$stage/usr/lib/sysctl.d/10-gtaxllte-console.conf"
install -D -m 0755 src/gtaxllte-powerkey "$stage/usr/libexec/gtaxllte-powerkey"
install -D -m 0755 src/gtaxllte-powerkey-start "$stage/usr/libexec/gtaxllte-powerkey-start"
install -D -m 0755 src/gtaxllte-power-action "$stage/usr/libexec/gtaxllte-power-action"
install -D -m 0644 src/gtaxllte-powerkey.service "$stage/usr/lib/systemd/system/gtaxllte-powerkey.service"
install -D -m 0644 src/10-gtaxllte-powerkey.conf "$stage/usr/lib/systemd/logind.conf.d/10-gtaxllte-powerkey.conf"
install -D -m 0755 src/gtaxllte-wifi-watchdog "$stage/usr/libexec/gtaxllte-wifi-watchdog"
install -D -m 0644 src/gtaxllte-wifi-watchdog.service "$stage/usr/lib/systemd/system/gtaxllte-wifi-watchdog.service"
install -D -m 0644 src/20-gtaxllte-ping.conf "$stage/usr/lib/sysctl.d/20-gtaxllte-ping.conf"
install -D -m 0644 src/10-gtaxllte-wlan.link "$stage/usr/lib/systemd/network/10-gtaxllte-wlan.link"
printf '#!/bin/sh\nset -e\nif [ "$1" = configure ]; then depmod -a %s; systemctl enable gtaxllte-bt-address.service gtaxllte-powerkey.service gtaxllte-wifi-watchdog.service >/dev/null 2>&1 || true; fi\n' "$kver" >"$stage/DEBIAN/postinst"
printf '#!/bin/sh\nset -e\nif [ "$1" = remove ]; then depmod -a %s || true; fi\n' "$kver" >"$stage/DEBIAN/postrm"
chmod 0755 "$stage/DEBIAN/postinst" "$stage/DEBIAN/postrm"
dpkg-deb --root-owner-group --build "$stage" debs/gtaxllte-drivers_1.9_arm64.deb
