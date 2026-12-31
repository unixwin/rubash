set -u
set -- "${!ZZZ_MISSING_@}"
printf 'at=%d\n' "$#"
set -- "${!ZZZ_MISSING_*}"
printf 'star=%d [%s]\n' "$#" "$1"
