cat <<E
$(printf 'out'; printf 'err' >&2; exit 7) \$HOME
E
