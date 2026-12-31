trap 'echo child-$?' SIGCHLD
/usr/bin/false
echo kept-$?
