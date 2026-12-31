trap 'echo second-$?; false' URG
trap 'kill -URG $$; echo first-$?; false' USR1
kill -USR1 $$
echo after-$?
