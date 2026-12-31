# Add uppercase mode to an already bound value
tag=soFt
typeset -u tag
echo "$tag"
tag=$tag
echo "$tag"
