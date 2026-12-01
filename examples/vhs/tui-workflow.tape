# VHS tape: select image → mark three drives → flash them all at once (demo mode, simulated writes)
#
# Every step waits for what it needs on the screen instead of for a fixed
# time, so a slow machine only makes the recording slower, not wrong.
Output docs/media/tui-workflow.gif
Set Shell "nu"
Set FontSize 14
Set Width 1400
Set Height 850
Set Theme "TokyoNight"

Hide
Type "use examples/vhs/setup.nu demo-env; demo-env; clear"
Enter
Type "./target/debug/flashkraft-tui"
Enter
Wait+Screen@30s /OS Image Writer/
Show
Sleep 1s
Type "/tmp/fk/debian-12.iso"
Sleep 800ms
Screenshot docs/media/tui-select-image.png
Sleep 1500ms
Enter
Wait+Screen@15s /Lexar JumpDrive/
Sleep 700ms
Down
Sleep 400ms
Type "m"
Sleep 400ms
Down
Sleep 400ms
Type "m"
Sleep 400ms
Down
Sleep 400ms
Type "m"
Sleep 1s
Screenshot docs/media/tui-select-drive.png
Sleep 1500ms
Enter
Wait+Screen@10s /Drive/
Sleep 1s
Screenshot docs/media/tui-drive-info.png
Sleep 1500ms
Type "f"
Wait+Screen@10s /ERASED/
Sleep 1s
Screenshot docs/media/tui-confirm.png
Sleep 1500ms
Type "y"
Wait+Screen@10s /Flashing 3 drives/
Sleep 3s
Screenshot docs/media/tui-flashing.png
Sleep 1500ms
Wait+Screen@60s /Flash completed/
Sleep 1500ms
Screenshot docs/media/tui-complete.png
Sleep 1s
Type "q"
Sleep 500ms
