trap 'echo outside-$?' ERR
v=$(false; echo survived)
echo result-"$v"
