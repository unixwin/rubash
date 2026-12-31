trap 'echo once; trap - CHLD' CHLD
/usr/bin/true
/usr/bin/true
echo end
