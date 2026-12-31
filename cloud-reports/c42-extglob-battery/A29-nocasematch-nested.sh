shopt -s extglob
shopt -s nocasematch
for v in KiTE kite KITEp N Q ''
do
    [[ $v == +(ki|@(TE|[n-p])) ]]
    printf '%s' "$?"
done
printf '\n'
