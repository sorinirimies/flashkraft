# VHS tape: the command line — list drives, flash with a typed confirmation,
# and a system drive refused (demo mode: fake drives, simulated writes)
Output docs/media/tui-cli.gif
Set Shell "nu"
Set FontSize 14
Set Width 1400
Set Height 850
Set Theme "TokyoNight"

Hide
Type "use examples/vhs/setup.nu demo-env; demo-env; $env.FLASHKRAFT_DEMO_STEP_MS = '40'; alias fk = ./target/debug/flashkraft-tui; clear"
Enter
Type "print ([RE ADY] | str join)"
Enter
Wait+Screen@30s /READY/
Type "clear"
Enter
Show
Sleep 800ms
Type "fk list"
Sleep 400ms
Enter
Wait+Screen@10s /Lexar/
Sleep 2s
Type "fk flash /tmp/fk/debian-12.iso /dev/sdb /dev/sdc"
Sleep 400ms
Enter
Wait+Screen@10s /Type 'yes'/
Sleep 1500ms
Type "yes"
Sleep 600ms
Enter
Wait+Screen@60s /sdc: written and verified/
Sleep 2s
Type "fk flash /tmp/fk/debian-12.iso /dev/nvme0n1 --yes"
Sleep 400ms
Enter
Wait+Screen@10s /system drive/
Sleep 1500ms
Sleep 1s
