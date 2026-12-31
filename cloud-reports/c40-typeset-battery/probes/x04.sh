# Remove export without removing the shell value
declare -x memo=keep
typeset +x memo
echo "$memo"
/usr/bin/printenv memo
