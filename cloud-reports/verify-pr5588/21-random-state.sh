RANDOM=534
expected=$RANDOM
RANDOM=534
names="${!RANDOM*}"
if [[ $RANDOM = "$expected" ]]; then
    printf 'same draw [%s]\n' "$names"
else
    printf 'changed draw [%s]\n' "$names"
    exit 1
fi
