# Demo environment for the VHS tapes and screenshots: fake drives, a throw-away
# HOME with a chosen theme and a little history, and a 700 MB sparse image.
# Never touches real drives.
#
#   use examples/vhs/setup.nu demo-env; demo-env "Tokyo Night"

# Earlier flashes the demo shows: image, drive, size in MB, seconds ago.
export const HISTORY = [
    ["/home/me/isos/debian-12.iso" "SanDisk Ultra (29.8 GB)" 700.0 600]
    ["/home/me/isos/debian-12.iso" "Kingston DataTraveler (14.6 GB)" 700.0 600]
    ["/home/me/isos/raspios-lite.img.xz" "Samsung BAR Plus (59.6 GB)" 4200.0 7200]
    ["/home/me/isos/ubuntu-24.04.iso" "SanDisk Ultra (29.8 GB)" 6100.0 172800]
]

# The history entries as settings-file records, `now` being a Unix time.
export def history-entries [now: int]: nothing -> list<record> {
    $HISTORY | each {|h|
        {image_path: $h.0, drive_label: $h.1, size_mb: $h.2, completed_at_unix: ($now - $h.3)}
    }
}

# The settings files of the demo HOME, as {path, text}. The history lives in
# the terminal UI's file only (all front-ends read all files and merge them).
export def settings-files [home: string, theme: string, now: int = 0]: nothing -> list<record<path: string, text: string>> {
    let dirs = [$"($home)/.config/flashkraft" $"($home)/Library/Application Support/flashkraft"]
    $dirs | each {|d|
        [tui-settings.json gui-settings.json web-settings.json] | each {|f|
            let doc = {theme: $theme}
            let doc = if $f == "tui-settings.json" and $now > 0 { $doc | insert flash_history (history-entries $now) } else { $doc }
            {path: $"($d)/($f)", text: (($doc | to json --raw) + "\n")}
        }
    } | flatten
}

# Point HOME at a fresh demo home with `theme` and create the sparse demo image.
export def --env demo-env [theme: string = "Tokyo Night"] {
    let home = "/tmp/fk/home"
    # The external rm: an interactive shell may alias nu's `rm` to `rm -i`,
    # which would ask a question nobody is there to answer.
    ^rm -rf $home
    let now = (date now | format date "%s" | into int)
    for f in (settings-files $home $theme $now) {
        mkdir ($f.path | path dirname)
        $f.text | save --force $f.path
    }
    ^truncate -s 700m /tmp/fk/debian-12.iso
    $env.FLASHKRAFT_DEMO = "1"
    $env.HOME = $home
    $env.XDG_CONFIG_HOME = $"($home)/.config"
    $env.FLASHKRAFT_CONFIG_DIR = $"($home)/.config/flashkraft"
}
