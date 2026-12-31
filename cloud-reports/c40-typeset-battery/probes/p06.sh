# Ask typeset to print an assignment-shaped operand
item=old
typeset -p item=new
echo "$?/$item"
