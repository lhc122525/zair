## Install

All releases are available [here](https://github.com/lhc122525/zair/releases/latest).

### macOS (Apple Silicon and Intel)

1. Download the installer for your Mac, open it, and drag Zair into your Applications folder.
    - [**Apple Silicon**](https://github.com/lhc122525/zair/releases/latest/download/Zair-aarch64.dmg) (M1 and later)
    - [**Intel**](https://github.com/lhc122525/zair/releases/latest/download/Zair-x86_64.dmg)

   Zair is not signed with an Apple Developer certificate yet, so macOS will block it the first time you open it.
2. Open Terminal and run:

   ```sh
   xattr -d com.apple.quarantine /Applications/Zair.app
   ```

> If you'd rather not use Terminal: open Zair once (you'll see a "Zair can't be opened" or "Apple could not verify" message), then go to **System Settings → Privacy & Security**, scroll down, and click **Open Anyway** next to Zair. Confirm with your password.

3. Open Zair normally.

#### Command line

To open files and folders from Terminal with `zair`, choose **Zair → Install CLI** from the menu bar. It adds `zair` to `/usr/local/bin` and may ask for your password.

If that fails, for example because your account isn't an admin, add it yourself without a password:

```sh
mkdir -p ~/.local/bin
ln -sf /Applications/Zair.app/Contents/MacOS/cli ~/.local/bin/zair
```

If `zair` still isn't found, add `~/.local/bin` to your `PATH` by adding this line to `~/.zshrc`, then open a new Terminal window:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

### Linux (x86-64 and AArch64)

Run this in a terminal:

```sh
curl -fsSL https://lhc122525.github.io/zair/install.sh | sh
```

It installs Zair into `~/.local`, adds the `zair` command, and adds Zair to your app menu with its icon. Run it again any time to reinstall. Zair keeps itself up to date after that.

#### Manual install

1. Download the tarball for your platform.
    - [**Linux x86-64**](https://github.com/lhc122525/zair/releases/latest/download/zair-linux-x86_64.tar.gz)
    - [**Linux AArch64**](https://github.com/lhc122525/zair/releases/latest/download/zair-linux-aarch64.tar.gz)

2. Unpack its contents into `~/.local`:

```sh
tar -xzf zair-linux-$(uname -m).tar.gz -C ~/.local
ln -sf ~/.local/zair.app/bin/zair ~/.local/bin/zair
```

Make sure `~/.local/bin` is on your `PATH`, then run `zair`. This doesn't add Zair to your app menu; the install command above does.

#### WSL2

On WSL2, Zair draws with the CPU by default because the WSL GPU driver isn't fully standards-compliant. To try the GPU instead, start Zair with:

```sh
WGPU_ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER=1 zair
```

### Windows (x86-64)

Download the [installer](https://github.com/lhc122525/zair/releases/latest/download/Zair-x86_64.exe) and click to run. The installer isn't code-signed, so Windows SmartScreen may warn you. Click **More info**, then **Run anyway**.
