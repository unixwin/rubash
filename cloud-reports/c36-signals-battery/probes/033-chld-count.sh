hits=0
trap '((++hits))' CHLD
/usr/bin/true
/usr/bin/false
/usr/bin/true
echo total-$hits
