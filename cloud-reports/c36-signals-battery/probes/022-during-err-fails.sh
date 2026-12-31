trap 'echo before-$?; false; echo after-$?' ERR
(exit 7)
echo outside-$?
