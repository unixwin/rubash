trap 'echo sig' USR2
trap 'echo err-$?; kill -USR2 $$; echo finish' ERR
false
echo status-$?
