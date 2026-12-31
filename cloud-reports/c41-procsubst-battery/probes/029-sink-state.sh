value=stone
echo fire > >(read value; printf 'child/%s' "$value")
printf 'parent/%s' "$value" >&2
