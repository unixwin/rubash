# Assign an uppercase default via parameter expansion
typeset -u city
echo "${city:=Lima}/$city"
