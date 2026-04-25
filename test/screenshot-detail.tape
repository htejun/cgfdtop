# vhs script: capture cgfdtop's detail view (with both charts).
# Run AFTER ./test/start-bg-workload.sh has been kicked off for at
# least a few minutes, so the 5-min and 1-hour charts have
# meaningful shape.
Output images/detail.gif
Set Shell bash
Set FontSize 18
Set Width 1600
Set Height 1000
Set TypingSpeed 5ms

Type `ssh -tt test bash /home/htejun/os/cgfdtop/test/demo-runner.sh`
Enter
Sleep 5s
Type "f"
Sleep 1s
Down
Down
Sleep 500ms
Enter
Sleep 4s
Screenshot images/detail.png
Type "q"
Sleep 1s
