#!/usr/bin/env nu
# ── FlashKraft · test_examples.nu ────────────────────────────────────
# The demo environment and the screenshot helpers under examples/.

use std/assert
use runner.nu *
use ../../examples/vhs/setup.nu [settings-files HISTORY]
use ../../examples/capture/gui.nu [SCENES settle-ms shot-env]
use ../../examples/capture/web.nu [shot-args default-browser]

const ROOT = path self ../..

def "test demo: every settings file of both config dirs gets the theme" [] {
    let files = settings-files /h "Tokyo Night"
    assert equal ($files | length) 6
    assert equal ($files.path | where ($it | str starts-with "/h/.config/flashkraft/") | length) 3
    assert equal ($files.path | where ($it | str starts-with "/h/Library/Application Support/flashkraft/") | length) 3
    assert equal ($files.text | uniq) ["{\"theme\":\"Tokyo Night\"}\n"]
}

def "test demo: the history is in the terminal file only, newest first" [] {
    let now = 1_800_000_000
    let files = settings-files /h "Tokyo Night" $now
    let with_history = ($files | where {|f| $f.text | str contains "flash_history" })
    assert equal ($with_history.path | path basename | uniq) ["tui-settings.json"]
    let doc = ($with_history.text.0 | from json)
    assert equal $doc.theme "Tokyo Night"
    assert equal ($doc.flash_history | length) ($HISTORY | length)
    let times = ($doc.flash_history | get completed_at_unix)
    assert equal $times ($times | sort --reverse)
    assert ($times | all {|t| $t < $now })
    assert equal ($doc.flash_history | columns) [image_path drive_label size_mb completed_at_unix]
}

def "test demo: the example scripts parse" [] {
    for f in [examples/vhs/setup.nu examples/capture/gui.nu examples/capture/web.nu] {
        assert (nu-check ($ROOT | path join $f)) $f
    }
}

def "test demo: the tapes load the Nushell demo environment" [] {
    for t in (glob ($ROOT | path join examples vhs *.tape)) {
        let text = open --raw $t
        assert ($text | str contains "Set Shell \"nu\"") $t
        assert ($text | str contains "use examples/vhs/setup.nu demo-env; demo-env") $t
        # Nushell runs a relative path only with a leading ./
        assert ($text | str contains "./target/debug/") $t
    }
}

def "test gui capture: the app is told the scene, the file and how long to wait" [] {
    let e = shot-env ready /o/gui-ready.png
    assert equal $e.FLASHKRAFT_SCENE "ready"
    assert equal $e.FLASHKRAFT_SHOT "/o/gui-ready.png"
    assert equal $e.FLASHKRAFT_SHOT_DELAY_MS "2500"
    assert equal (shot-env flashing /o/x.png | get FLASHKRAFT_SHOT_DELAY_MS) "4500"
    assert ((settle-ms flashing) > (settle-ms ready))
}

def "test gui capture: every scene is one the app knows" [] {
    let source = (open --raw ($ROOT | path join crates flashkraft-gui src core state.rs))
    for scene in ($SCENES | where $it != "home") {
        assert ($source | str contains $"\"($scene)\"") $"the app has no scene ($scene)"
    }
    assert equal ($SCENES | uniq | length) ($SCENES | length)
}

def "test web capture: the browser screenshots the url at the size" [] {
    let a = shot-args /o/x.png 420 1100 "http://127.0.0.1:3978/history"
    assert ("--window-size=420,1100" in $a)
    assert ("--screenshot=/o/x.png" in $a)
    assert equal ($a | last) "http://127.0.0.1:3978/history"
}

def "test web capture: macOS defaults to Brave" [] {
    assert ((default-browser macos) | str ends-with "Brave Browser")
}

def main [] { run-tests }
