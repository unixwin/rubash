# Unset the literal star key beside an at-sign and an ordinary key
declare -A box=(['*']=star ['@']=at [q]=keep)
unset 'box[*]'
echo "${#box[@]}:${box[q]-gone}"
