# Convert the case of an exported value before and after reassignment
declare -ux badge=staff
/usr/bin/printenv badge
badge=admin
/usr/bin/printenv badge
