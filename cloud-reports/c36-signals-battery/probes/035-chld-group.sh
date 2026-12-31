trap 'echo group-$?' CHLD
( exit 9 )
echo outer-$?
