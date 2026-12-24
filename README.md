# bloodstream 🩸

Spotify in your terminal, written in [Blood](https://github.com/anomalyco/blood).

![Liked songs, with the sidebar and album artwork on the left and the player along the bottom](docs/liked.png)

Search as you type, discover new releases and playlists by genre, browse your playlists, liked songs, albums, history, top tracks and queue, and control playback on any of your Spotify devices.

Music plays on the computer you run bloodstream on, through a player built into it, and stops when you quit. No Spotify app is needed. If music is already playing on another device when you start, it is left alone until you play, resume or skip something. To play somewhere else, pick a device under `9` Devices; that lasts until you quit.

## Requirements

- Spotify **Premium**
- Arch Linux (or any Linux with glibc 2.27+, x86-64 with AVX2 or arm64), or macOS 15+ on **Apple Silicon**. Blood has no Intel Mac compiler.
- To build from source: `sudo pacman -S --needed clang curl git alsa-lib pkgconf` on Arch, `xcode-select --install` on macOS.

## Install

### From a release

Every merge to `main` publishes a release. The Mac build joins it later, once GitHub has a Mac free, and this link gives the newest release that has one. On an Apple Silicon Mac:

```sh
curl -fsSLO https://github.com/rossvz/bloodstream/releases/latest/download/bloodstream-macos-arm64.tar.gz
tar -xzf bloodstream-macos-arm64.tar.gz
./bloodstream login
```

On Linux use `bloodstream-linux-x86_64.tar.gz` or `bloodstream-linux-arm64.tar.gz`. Release binaries need no compiler.

The macOS binary is not notarised. If you download it with a browser, macOS blocks it until you run `xattr -d com.apple.quarantine bloodstream`.

### From source

```sh
./install.sh
```

This installs the Blood 0.0.22 compiler into `~/.blood` and Rust into `~/.cargo` if you don't have them, builds bloodstream and copies it to `~/.local/bin`.

## Update

```sh
bloodstream update
```

This replaces the `bloodstream` you ran with the newest release that has a build for your computer, wherever it is installed. It needs no compiler, and it also replaces a build you made from source.

## Log in

```sh
bloodstream login
```

Spotify requires each app to have its own client ID, so the first login walks you through creating one:

1. Open <https://developer.spotify.com/dashboard> and choose **Create app**.
2. Set the redirect URI to exactly `http://127.0.0.1:8888/callback`.
3. Select **Web API**, save, and copy the **Client ID**.

Your browser then opens to approve access. A client secret is optional: leave it blank and the login uses PKCE, which needs none.

Then a second approval lets the built-in player stream music. It is separate because Spotify does not offer streaming to apps like the one you just created, so the player signs in as Spotify's own desktop client. Do this once on each computer.

Over SSH, use `bloodstream login --manual` and paste the redirected address back.

## Use

```sh
bloodstream                 # the interface
bloodstream search boards of canada
bloodstream status
bloodstream play            # pause, next, prev, devices, logout
```

The interface opens on your playlists, with the other views in the sidebar. Press `?` to see the shortcuts:

| Key | Action |
|---|---|
| `1`–`9`, `Tab`, `Shift-Tab` | Search, Discover, Playlists, Liked, Albums, Recent, Top, Queue, Devices |
| `/` | type a search (`Esc` or `↓` leaves the field, `Tab` while typing cycles all, songs, artists, albums, playlists) |
| `j` `k` `↑` `↓`, `g` `G`, `PgUp` `PgDn` | move |
| `Enter` / `Esc`, `h` | play or open / back |
| `P` | play the whole album, playlist or artist |
| `f` / `R` | filter the list / reload |
| `Space`, `n`, `p` | play or pause, next, previous |
| `←` | go back a level, then to the views |
| `→` | move from the views to the list |
| `Shift-←` `Shift-→`, `+` `-` | seek 10 s, volume |
| `s`, `r` | shuffle, repeat |
| `a`, `l`, `L` | queue, save to library, remove from library |
| `t` | choose a theme |
| `?`, `q` | help, quit |

The mouse works too: scroll, click to select, click again to open, click a view, a search filter or the play button.

![Search results grouped into songs, artists, albums and playlists](docs/search.png)

### Discover

Spotify gives personal apps no charts, recommendations or editorial playlists. Discover is built from what is left: albums released in the last two weeks, your top artists of the last four weeks, and playlists made by listeners, by genre or for what is trending. Each row is one entry in `discover.blood`.

### Playlist folders

Playlists keep the order and folders you gave them in Spotify. `Enter` opens or closes a folder, `Esc` inside one closes it, and `f` also finds playlists in closed folders. Spotify's Web API leaves folders out, so they come from the built-in player: they need its login, appear a few seconds after the first start, and follow changes within two minutes. Without it the list is flat.

### Album artwork

The cover of the current song sits in the bottom left corner. Kitty and Ghostty show the real picture. Other terminals draw it with colored blocks, and so does tmux. It needs a window at least 72 columns wide and 20 rows high, and grows with the height.

### Themes

`t` opens the theme picker, which previews each theme as you move. `Enter` keeps it, `Esc` goes back. The dark themes are Catppuccin (Mocha, the default), Everforest, Gruvbox, Tokyo Night, Nord and Original, the first green on black look. The light ones are Rosé Pine Dawn, Catppuccin Latte, Tokyo Night Light, Everforest Light and Black on White. Each is one entry in `theme.blood`.

![The six themes: Catppuccin, Everforest, Gruvbox, Tokyo Night, Nord and Original](docs/themes.png)

## Files

In `~/.config/bloodstream` (or `$XDG_CONFIG_HOME/bloodstream`), readable only by you:

- `config.json`: client ID, optional secret, and the callback `port` (change it if 8888 is taken, and update the redirect URI to match). Add `"device"` if Spotify lists this computer under a name other than its own; `bloodstream devices` shows the names. Set `"player": "app"` to play through the Spotify app instead of the built-in player
- `tokens.json`: your login
- `engine/`: the player's login and volume, and `engine.log`, which says why when there is no sound
- `settings.json`: the theme you picked

`BLOODSTREAM_CLIENT_ID` and `BLOODSTREAM_CLIENT_SECRET` override the file, as does `BLOODSTREAM_DEVICE`.

## Limits

- **Blood is early pre-alpha and its TLS library is unaudited.** Your Spotify tokens travel over it. The Blood authors say not to use it in production.
- Spotify's rules for personal (development mode) apps:
  - Search returns 10 results per type at a time; more load as you scroll.
  - Spotify does not share the songs of some playlists, such as its own. `P` asks Spotify to play them anyway.
  - Artist top tracks, charts and recommendations are not available.
- **The player is unofficial.** It uses [librespot](https://github.com/librespot-org/librespot) (MIT licence), an independent reimplementation of Spotify's protocol that Spotify does not support. A change on Spotify's side can break it until librespot catches up.
- HTTP proxies are not supported.

## Develop

The player in `engine/` is a Rust library linked into the program, so build it first:

```sh
(cd engine && cargo build --release && cargo test --release)
blood test
blood check && blood lint
```

To search more random sessions than usual, check memory and threads, and time the list code:

```sh
blood test --release --seeds 200 'bloodstream.random session: lists stay whole and finish loading'
blood test --asan && blood test --tsan
blood bench
```

End to end without a Spotify account, against the fake server:

```sh
python3 tests/fake_spotify.py 9911
```

Then, in another terminal:

```sh
export BLOODSTREAM_API_BASE=http://127.0.0.1:9911/v1 BLOODSTREAM_ACCOUNTS_BASE=http://127.0.0.1:9911
export XDG_CONFIG_HOME=/tmp/bloodstream-test BLOODSTREAM_CLIENT_ID=test BLOODSTREAM_DEVICE="Fake Speaker"
bloodstream login
bloodstream
```

The built-in player cannot connect to the fake server, so the second login is skipped there.

The address overrides are honoured only for `127.0.0.1`.
