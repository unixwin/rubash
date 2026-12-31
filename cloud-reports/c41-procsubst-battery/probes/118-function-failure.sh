fail() { echo lid; return 39; }
cat <(fail)
wait "$!"
