exec 5< <(sleep .02; printf 'cube\n')
read -u 5 -r shape
echo "$shape"
exec 5<&-
