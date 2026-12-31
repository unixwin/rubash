# Ask for indirect expansion of a name in a three-link cycle
declare -n one=two two=three three=one
echo "target=${!two}"
