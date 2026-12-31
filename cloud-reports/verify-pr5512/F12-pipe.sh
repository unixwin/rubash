trap 'old' USR1
printf 'data\n' | { read -r word; trap "$word" TERM; trap -p; }
trap -p
