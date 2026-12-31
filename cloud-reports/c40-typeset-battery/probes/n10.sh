# Target an associative element from a second reference
declare -A colors=([warm]=red)
declare -n slot='colors[warm]' brush=slot
brush+=dish
echo "${colors[warm]}:${!brush}"
