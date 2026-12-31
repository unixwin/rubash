trap 'echo error-$?' ERR
trap 'echo reap-$?' CHLD
/usr/bin/false
echo post-$?
