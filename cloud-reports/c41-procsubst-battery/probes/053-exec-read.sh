exec 7< <(printf 'lip\nlid\n')
read -r -u 7 first
cat <&7
exec 7<&-
echo "$first"
