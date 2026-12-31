exec 6< <(sleep .25; echo snail)
read -r -t .03 -u 6 a
echo "poll=$?"
read -r -u 6 b
printf '<%s>' "$b"
exec 6<&-
