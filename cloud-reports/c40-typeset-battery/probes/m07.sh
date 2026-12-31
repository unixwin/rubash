# Use unindexed assignment to introduce key zero
typeset -A names=([one]=one)
names=zero
echo "$names|${names[0]}|${names[one]}"
