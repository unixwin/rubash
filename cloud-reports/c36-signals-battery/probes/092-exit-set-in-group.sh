trap 'echo parent-$?' EXIT
( trap 'echo child-$?' EXIT; exit 7 )
echo resumed-$?
