# Write a new key to a readonly associative array
typeset -Ar set1=([k]=old)
set1[q]=add
echo "$?:${#set1[@]}"
