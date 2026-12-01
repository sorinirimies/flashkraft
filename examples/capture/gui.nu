#!/usr/bin/env nu
# Screenshots of the desktop GUI — on Linux, macOS and Windows alike.
#
#   nu examples/capture/gui.nu <out-dir> <theme> <scene> [scene ...]
#
# Runs target/debug/flashkraft in demo mode (fake drives, simulated writes)
# and saves <out-dir>/gui-<scene>.png for each scene. The picture is taken
# by the app itself (FLASHKRAFT_SHOT, demo mode only): no window manager, no
# screen-capture permission, no other window can get in the way.
#
# Scenes: home ready drives batch confirm flashing complete url tools
#         tools-review tools-running tools-done settings

use ../vhs/setup.nu demo-env

const ROOT = path self ../..

# Every scene the app knows (see FlashKraft::apply_demo_scene).
export const SCENES = [home ready drives batch confirm flashing complete url tools tools-review tools-running tools-done settings]

# Milliseconds to let a scene settle before the picture is taken: a flash
# needs time to show progress, the rest only to draw.
export def settle-ms [scene: string]: nothing -> int {
    if $scene == "flashing" { 4500 } else { 2500 }
}

# The environment that makes the app take `scene` and write `file`.
export def shot-env [scene: string, file: string]: nothing -> record {
    {
        FLASHKRAFT_SCENE: $scene
        FLASHKRAFT_SHOT: $file
        FLASHKRAFT_SHOT_DELAY_MS: (settle-ms $scene | into string)
        FLASHKRAFT_DEMO_STEP_MS: "250"
    }
}

def main [out: string, theme: string, ...scenes: string] {
    let unknown = ($scenes | where {|s| $s not-in $SCENES })
    if ($unknown | is-not-empty) {
        print -e $"unknown scene: ($unknown | str join ', ') — known: ($SCENES | str join ' ')"
        exit 1
    }
    mkdir $out
    demo-env $theme
    let app = ($ROOT | path join target debug flashkraft)
    mut failed = []
    for scene in $scenes {
        let file = ($out | path expand | path join $"gui-($scene).png")
        rm -f $file
        # `home` is the start screen: the app is told no scene.
        let env_vars = (shot-env $scene $file | if $scene == "home" { reject FLASHKRAFT_SCENE } else { $in })
        let run = (with-env $env_vars { ^$app | complete })
        if ($file | path exists) and (ls $file | get size.0) > 0b {
            print $"wrote ($file)"
        } else {
            print -e $"FAILED ($scene): ($run.stderr | str trim)"
            $failed = ($failed | append $scene)
        }
    }
    if ($failed | is-not-empty) { exit 1 }
}
