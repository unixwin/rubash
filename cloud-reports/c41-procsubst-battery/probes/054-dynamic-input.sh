exec {slot}< <(echo coin)
read -r -u "$slot" value
exec {slot}<&-
echo "$value"
