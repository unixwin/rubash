trap 'echo notice' USR1
trap 'echo begin; kill -USR1 $$; echo stop' CHLD
/usr/bin/true
echo main
