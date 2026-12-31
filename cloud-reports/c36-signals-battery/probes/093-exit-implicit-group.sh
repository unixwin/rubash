( trap 'echo cleanup-$?' EXIT; false )
echo seen-$?
