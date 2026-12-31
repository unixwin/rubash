trap 'echo one; trap "echo two" CHLD' CHLD
/usr/bin/true
/usr/bin/true
echo done
