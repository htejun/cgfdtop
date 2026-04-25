# Hero GIF: shows the live TUI in action.
#
# Pre-warms the synthetic workload for 5 min (off-screen via Hide) so
# the 5-min chart is fully populated, then records a tight workflow:
# table view → Enter → detail view with live chart updates.
#
# Usage: cd ~/os/cgfdtop && vhs test/screenshot-hero.tape
Output images/hero.gif
Set Shell bash
Set FontSize 16
Set Width 1400
Set Height 880
Set TypingSpeed 5ms
Set PlaybackSpeed 1.0

Hide
Type `ssh -tt test bash /home/htejun/os/cgfdtop/test/demo-runner.sh`
Enter
Sleep 305s             # warmup workload + cgfdtop
Type "f"               # sort by FDs (workload now top)
Sleep 1s
Show
# ---- recording starts here ----
Sleep 4s               # table view, live updates visible (history column scrolls)
Enter                  # open detail
Sleep 8s               # watch the charts update over a full churn cycle
Sleep 1s
Hide
Type "q"
Sleep 1s
