# VHS tape: cycle through colour themes (Ctrl+T) on the drive picker
Output docs/media/tui-themes.gif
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
Type "/tmp/fk/debian-12.iso"
Enter
Wait+Screen@15s /Lexar JumpDrive/
Sleep 500ms
Down
Sleep 300ms
Type "m"
Down
Type "m"
Show
Sleep 1s
Ctrl+T
Sleep 1200ms
Ctrl+T
Sleep 1200ms
Ctrl+T
Sleep 1200ms
Ctrl+T
Sleep 1200ms
Ctrl+T
Sleep 1200ms
Escape
Escape
