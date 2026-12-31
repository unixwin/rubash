# Combine export and nameref at creation
text=word
typeset -nx view=text
declare -p text view
/usr/bin/printenv text view
