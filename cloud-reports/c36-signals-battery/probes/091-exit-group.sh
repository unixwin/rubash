trap 'echo root-$?' EXIT
( echo nested; exit 6 )
echo result-$?
