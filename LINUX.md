# AlignLyrics on Linux

## A server (Debian in Proxmox)

Use a Debian 13 container. 4 GB of memory and 20 GB of disk plus your library is comfortable.
Under Options > Features, tick Nesting.
On a processor without AVX2 (many Celerons and Pentiums) the server is built without the AI engine: it
can't do AI work or Automix beat matching, and can't hand out the Linux helper.

1. On the Windows PC, close AlignLyrics and run `move-to-linux.bat`. It makes `%USERPROFILE%\alignlyrics-move`.
2. Copy that folder to the server, for example with WinSCP.
3. On the server, as root:

       cd alignlyrics-move/app
       sh install-server.sh --from ..

4. Open `http://<server address>:8317` and sign in as before.

AI work is off on the server. Jobs wait for a lent PC: run the helper on it, open the account page
there, press "Set up this PC", then switch on "Lend it". The switch also works from any other device.
Lent PCs render lyrics videos too (they need Chrome, Chromium or Edge); with none free, the server
renders them.

With no accounts yet (no `--from`), the server prints a setup code; see it with
`journalctl -u alignlyrics`.

To update, copy the new source over and run `sh install-server.sh` again.

Logs: `journalctl -u alignlyrics -f`, or `/var/lib/alignlyrics/.config/alignlyrics/server.log`. The
helper keeps `helper.log` in its own folder. Both are set aside at 5 MB.

Forgotten password: `systemctl stop alignlyrics`, `alignlyrics password <username>`,
`systemctl start alignlyrics`.

The Linux helper the server hands out runs on PCs with Ubuntu 24.04, Debian 13 or newer.

## A desktop

Run `sudo apt install ffmpeg build-essential pkg-config libssl-dev`, install Rust (https://rustup.rs), then
run `sh start.sh`. Models go in
`~/Downloads/hubertfa-model`.

## Graphics card on a lent Linux PC

The Linux helper uses an AMD or NVIDIA card through Vulkan. It needs the card's Vulkan driver (Debian and Ubuntu: `sudo apt install mesa-vulkan-drivers libvulkan1`; Fedora, also inside a toolbox: `sudo dnf install mesa-vulkan-drivers vulkan-loader`). Keep `libwebgpu_dawn.so` next to the helper. Without a usable card it uses the processor. An empty file named `no-gpu.txt` in the helper's data folder turns the card off.
