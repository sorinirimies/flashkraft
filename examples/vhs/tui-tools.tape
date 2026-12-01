# VHS tape: the drive tools (Ctrl+O, or F2) — check a drive for fake capacity
# (demo mode: fake drives, a simulated check). Waits for the screen, not the clock.
Output docs/media/tui-tools.gif
Set Shell "nu"
Set FontSize 14
Set Width 1400
Set Height 850
Set Theme "TokyoNight"

Hide
Type "use examples/vhs/setup.nu demo-env; demo-env; $env.FLASHKRAFT_DEMO_STEP_MS = '90'; clear"
Enter
Type "./target/debug/flashkraft-tui"
Enter
Wait+Screen@30s /OS Image Writer/
Show
Sleep 1s
Ctrl+O
Wait+Screen@10s /SanDisk Ultra/
Sleep 1s
Down
Sleep 500ms
Enter
Wait+Screen@10s /What to do with it/
Sleep 1s
Down
Sleep 300ms
Down
Sleep 300ms
Down
Sleep 600ms
Enter
Wait+Screen@10s /to go on/
Sleep 1s
Type "y"
Wait+Screen@10s /MB\/s/
Sleep 1500ms
Wait+Screen@30s /Done/
Sleep 1500ms
Sleep 1s
Enter
Sleep 1s
Escape
Sleep 500ms
Escape
Sleep 800ms
