# Opt out of automatic export in the declaring command
set -a
declare +x parcel=local
set +a
declare -p parcel
/usr/bin/printenv parcel
