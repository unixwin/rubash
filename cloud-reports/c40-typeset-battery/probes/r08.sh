# Write with printf -v to a locked variable
typeset -r fmt=keep
printf -v fmt '%04d' 17
echo "$?/$fmt"
