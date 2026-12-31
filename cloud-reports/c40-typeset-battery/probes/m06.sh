# Append to an existing key inside a compound assignment
declare -A text=([en]=rain)
text+=([en]+=bow [fr]=pluie)
echo "${text[en]}:${text[fr]}"
