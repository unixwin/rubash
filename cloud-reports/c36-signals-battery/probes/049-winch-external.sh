trap 'echo resize' WINCH
/usr/bin/kill -WINCH $$
echo survived-$?
