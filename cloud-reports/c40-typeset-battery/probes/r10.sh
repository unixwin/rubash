# Postincrement an integer marked readonly
declare -ir meter=10
((meter++))
echo "after:$?:$meter"
