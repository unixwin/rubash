# Apply readonly to a nameref using a later declaration
value=v
declare -n pointer=value
declare -r pointer
declare -p pointer value
value=w
