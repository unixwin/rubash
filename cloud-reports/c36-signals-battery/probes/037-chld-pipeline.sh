n=0
trap '((++n))' SIGCHLD
/usr/bin/printf abc | /usr/bin/wc -c
echo changes-$n
