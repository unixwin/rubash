# Address an associative element using printf -v
declare -Al titles
id='part 2'
printf -v 'titles[$id]' '%s-%d' BOOK 8
echo "${titles[part 2]}"
