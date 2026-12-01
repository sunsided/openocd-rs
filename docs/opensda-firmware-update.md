# Update the OpenSDA firmware of an old FRDM board on Linux

This guide replaces the PEmicro firmware of the OpenSDA debug interface on an NXP (Freescale)
FRDM board with SEGGER's J-Link OpenSDA firmware. OpenOCD has no driver for the PEmicro
debug protocol. With J-Link firmware, OpenOCD uses its `jlink` driver, and probe-rs and
SEGGER's own tools work too.

The guide was written for an FRDM-KL25Z with OpenSDA **v1** and bootloader **1.05**
(2012), on Ubuntu, in December 2026. Other boards with OpenSDA v1 (FRDM-KL26Z, FRDM-KL46Z,
FRDM-K20D50M and others) behave the same way. Only the J-Link file is different.

## Read this first

- **The cause:** OpenSDA bootloaders up to version 1.10 do not work with Linux. PEmicro
  confirms this, and requires Windows XP or Windows 7 to update them. Bootloader 1.11
  works with Linux. The update to 1.11 is therefore done one time in a Windows 7 virtual
  machine. Later firmware changes work directly on Linux.
- **Linux must not touch the bootloader drive.** When the kernel and udisks probe the
  drive of an old bootloader, the reads near its end time out. On the computer of this
  test, that hung a kernel USB worker (`usb_hub_wq`), caused RCU stalls, and needed a
  reboot. Step 1 prevents this.
- **Do not interrupt the bootloader update.** PEmicro's release notes warn that an
  interrupted bootloader update can lock the OpenSDA controller for good on some early
  MicroBoot versions. Keep the USB cable connected and the computer awake until the
  update reports success.
- **Do not copy firmware onto the bootloader drive from Linux** while the bootloader is
  older than 1.11. It erases the current OpenSDA application and then does not finish
  (see [What did not work](#what-did-not-work)).

## What you need

- The board, connected **directly** to the computer, not through a chain of hubs.
- From [PEmicro's OpenSDA page](https://www.pemicro.com/opensda/): the "Firmware Apps"
  ZIP. It contains `OpenSDA_Bootloader_Update_App_v111_2013_12_11.zip`, which contains
  `BOOTUPDATEAPP_Pemicro_v111.SDA`.
- From [SEGGER's J-Link downloads](https://www.segger.com/downloads/jlink/), section
  "J-Link OpenSDA - Board-Specific Firmwares": the file for your board, for example
  `12_OpenSDA_FRDM-KL25Z.bin`. SEGGER makes you accept its terms of use first.
- A Windows 7 virtual machine. Microsoft's former "IE11 on Windows 7" developer image is
  archived at the [Internet Archive](https://archive.org/details/ie11.win7.virtualbox).
  Its integrity cannot be checked, so keep the VM without a network connection.
- QEMU with KVM (`qemu-system-x86`), `genisoimage`, and a VNC viewer.

## Step 1: Keep Linux away from the OpenSDA drive

With the board **disconnected**, tell the kernel's USB storage driver to ignore the
OpenSDA device (USB `2504:0200`):

```bash
sudo modprobe usb_storage
cat /sys/module/usb_storage/parameters/quirks
```

If the value is empty:

```bash
echo '2504:0200:i' | sudo tee /sys/module/usb_storage/parameters/quirks
```

The flag `i` (`IGNORE_DEVICE`) stops `usb-storage` from binding to the device. USB
passthrough to a virtual machine still works. The setting is lost at the next reboot. If
the value was not empty, append `,2504:0200:i` to the old value instead.

## Step 2: Put the firmware files on a CD image

The virtual machine gets the files through a virtual CD:

```bash
mkdir -p /tmp/opensda
cp BOOTUPDATEAPP_Pemicro_v111.SDA 12_OpenSDA_FRDM-KL25Z.bin /tmp/opensda/
genisoimage -J -R -o /tmp/opensda.iso /tmp/opensda
```

## Step 3: Start the Windows 7 virtual machine

Run QEMU from the directory of the extracted image:

```bash
sudo qemu-system-x86_64 \
  -machine pc \
  -accel kvm \
  -cpu qemu64,-svm \
  -smp 2 \
  -m 2048 \
  -drive 'file=IE11 - Win7-disk001.vmdk,format=vmdk,if=ide,aio=threads' \
  -snapshot \
  -vga std \
  -display none \
  -vnc 127.0.0.1:0 \
  -nic none \
  -device piix3-usb-uhci,id=uhci \
  -cdrom /tmp/opensda.iso \
  -monitor stdio \
  -no-reboot
```

- `piix3-usb-uhci` is necessary. OpenSDA is a USB full-speed device, and a QEMU EHCI
  controller accepts only high-speed devices.
- `-snapshot` leaves the VMDK file unchanged; `-nic none` keeps the VM offline.
- `aio=threads` avoids the `io_uring` disk backend.
- `-vnc` avoids display problems of a root process on the desktop.

Connect to the screen with a VNC viewer at `127.0.0.1:5900`, and wait until the Windows
desktop appears.

## Step 4: Connect the board in bootloader mode

1. Hold the **RESET** button of the board, plug the USB cable into the **SDA** port, and
   release the button after about two seconds. The OpenSDA LED blinks.
2. On Linux, check that the kernel left the device alone. `lsusb -d 2504:0200` shows the
   device, and `lsblk` shows **no** new disk.
3. In the QEMU monitor (the terminal of QEMU), give the device to Windows:

   ```text
   device_add usb-host,bus=uhci.0,vendorid=0x2504,productid=0x0200,id=opensda
   info usb
   ```

Windows shows a drive with the name `BOOTLOADER`. Open `SDA_INFO.HTM` on it and read
the bootloader version (`BOOTVER`).

## Step 5: Update the bootloader to 1.11

Skip this step if the bootloader is already 1.11.

1. Copy `BOOTUPDATEAPP_Pemicro_v111.SDA` from the CD to the root of `BOOTLOADER`. Copy
   only this `.SDA` file, extracted from its ZIP (step 2), never a ZIP archive.
2. Open `LASTSTAT.TXT` on the drive and check that the programming was successful. Open
   it again if it shows old text.
3. Eject the drive in Windows.
4. Unplug the board and plug it in again **without** holding RESET. The update runs by
   itself and takes less than 15 seconds. Do not disconnect the board during this time.
5. When the green LED blinks at half-second intervals, the `BOOTLOADER` drive comes back.
   If Windows does not see it, attach the device again in the QEMU monitor:

   ```text
   device_del opensda
   device_add usb-host,bus=uhci.0,vendorid=0x2504,productid=0x0200,id=opensda
   ```

6. Check that `SDA_INFO.HTM` now shows bootloader version 1.11.

## Step 6: Install the J-Link firmware

1. Enter bootloader mode again (step 4).
2. Copy `12_OpenSDA_FRDM-KL25Z.bin` to the root of `BOOTLOADER`.
3. Check `LASTSTAT.TXT`, eject the drive, and plug the board in again without holding
   RESET.

Shut down Windows; you can close QEMU. With bootloader 1.11, later firmware changes can be
done directly on Linux, but keep the VM image for other old boards.

## Step 7: Check the result on Linux

```bash
lsusb -d 1366:
```

lists the SEGGER devices; the board is a new entry `J-Link`. Its product ID depends on the
firmware build (`1366:1015` on this FRDM-KL25Z, `1366:0101` on an FRDM-KL26Z with an older
build). OpenOCD connects with:

```bash
openocd -f interface/jlink.cfg -c "transport select swd" -f target/kl25.cfg
```

Expected log lines: `J-Link OpenSDA compiled ...`, `VTarget = 3.300 V`, and
`Cortex-M0+ r0p0 processor detected`. On the FRDM-KL25Z of this test, `SIM_SDID`
(`0x40048024`) reads `0x25152486`.

To undo step 1 without a reboot, remove `2504:0200:i` from
`/sys/module/usb_storage/parameters/quirks` again.

## What did not work

These attempts came first, in this order. Each one has a reason not to repeat it.

1. **Plain bootloader mode on Linux.** The drive did not appear. udisks and `blkid` read
   near the end of the 1 GB size that the bootloader reports, these reads timed out
   (`DID_TIME_OUT`, `I/O error ... sector 1983744`), and the kernel dropped the device.
2. **Manual access with udev paused.** With `systemctl stop udisks2.service` and
   `udevadm control --stop-exec-queue`, the first sectors could be read, and
   `mount -t vfat -o ro /dev/sda` worked. That showed the bootloader version (1.05).
   `blkid` still hung. Note: Ubuntu's Rust `dd` (uutils) fails with `iflag=direct` on
   this device because of an alignment bug of its own; plain `dd` without `iflag=direct`
   works.
3. **Copying the bootloader update from Linux.** The copy through the Linux FAT driver
   started the programming, erased the existing OpenSDA application (`APPVER` became
   0.00), and never finished: `LASTSTAT.TXT` stayed at `Programming...`. Renaming the
   file did not help. The board was not bricked: the bootloader still answered.
4. **`mtools` instead of the kernel's FAT driver.** It could not read the emulated FAT of
   the bootloader at all.
5. **A Windows 7 VM through libvirt and virt-manager.** It added problems (a locked disk
   image, a crash at boot) without benefit. Plain QEMU with the VMDK and `-snapshot` is
   simpler.
6. **QEMU with a GTK window.** As root, QEMU had no access to the desktop session and ran
   without a window. VNC (`-display none -vnc 127.0.0.1:0`) works.
7. **USB passthrough on an EHCI controller** (`-device usb-ehci`). QEMU attached the
   device, but Windows never saw the drive: EHCI accepts only high-speed devices.
   `piix3-usb-uhci` works.
8. **Passthrough while the kernel still claimed the device.** Without the
   `usb_storage` quirk, the kernel probed the drive before QEMU could take it. On this
   computer that ended in a hung `usb_hub_wq` worker and RCU stalls, and only a reboot
   helped. The kernel already had an earlier Oops at that time, so the bootloader is
   probably not the only cause, but step 1 avoids the probing entirely.

Other possible routes that were not tried: a Windows 10 computer with the
[workaround of mcuoneclipse](https://mcuoneclipse.com/2018/04/10/recovering-opensda-boards-with-windows-10/),
and reprogramming the OpenSDA controller (a Kinetis K20) through its own SWD header
with an external debug adapter.

## Sources

- [PEmicro: OpenSDA](https://www.pemicro.com/opensda/) (firmware, bootloader update,
  Linux limits of bootloaders up to 1.10)
- [SEGGER: J-Link OpenSDA firmware](https://www.segger.com/downloads/jlink/)
- [mcuoneclipse: Recovering OpenSDA boards with Windows 10](https://mcuoneclipse.com/2018/04/10/recovering-opensda-boards-with-windows-10/)
- [Internet Archive: IE11 on Windows 7 (VirtualBox)](https://archive.org/details/ie11.win7.virtualbox)
- Linux kernel, `usb-storage` module parameter `quirks`
  ([kernel-parameters](https://www.kernel.org/doc/html/latest/admin-guide/kernel-parameters.html),
  `usb-storage.quirks`)
