# Modify an inherited exported variable using an integer attribute
declare -i TZ=10-3
/usr/bin/printenv TZ
declare -p TZ
