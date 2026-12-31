a=(ba aaa 'x y')
shopt -s dotglob
printf '[%s]' ${a[@]#[aA]?} d/*.* $((${#a[@]} * ${u:-2}))
