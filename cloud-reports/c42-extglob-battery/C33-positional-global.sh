shopt -s extglob
set -- oolong 'a bee' '' meet
printf '%s\0' "${@//+(o|e)/!}"
