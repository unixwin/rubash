readonly feed=<(printf past)
echo "$feed"
read -r item < "$feed"
