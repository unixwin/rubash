trap 'echo above-$?' ERR
( false; echo child; exit 5 )
echo parent-$?
