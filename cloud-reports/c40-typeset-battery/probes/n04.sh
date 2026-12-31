# Change the middle binding using a second nameref declaration
a=old b=new
typeset -n mid=a top=mid
declare -n mid=b
top+=!
echo "$a/$b/${!top}"
