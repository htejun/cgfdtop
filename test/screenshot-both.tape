# Capture both the table and the detail screenshots in one session,
# with a 5-min warmup so the 5-minute detail chart is fully populated
# and the 1-hour chart shows shape rather than a single dot.
#
# Hide the long sleep so the resulting GIF doesn't include 5 min of
# black screen.
Output images/screenshot-session.gif
Set Shell bash
Set FontSize 18
Set Width 1600
Set Height 1000
Set TypingSpeed 5ms

Hide
Type `ssh -tt test bash /home/htejun/os/cgfdtop/test/demo-runner.sh`
Enter
Sleep 305s             # 5 min + 5 sec — fills the 5-min chart
Show
Type "f"               # explicit sort by FDs (workload is now top)
Sleep 2s
Screenshot images/table.png
Sleep 500ms
Enter                  # detail of top row = the leaking workload
Sleep 3s
Screenshot images/detail.png
Sleep 1s
Type "q"
Sleep 1s
