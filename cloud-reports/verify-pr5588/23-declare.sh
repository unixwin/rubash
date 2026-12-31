unset EPOCHSECONDS
declare EPOCHSECONDS
printf 'declared=[%s]\n' "${!EPOCHSECONDS*}"
EPOCHSECONDS=
printf 'empty=[%s]\n' "${!EPOCHSECONDS*}"
