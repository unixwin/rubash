# Quote associative keys and values containing special characters
declare -A names=(['a b']='c"d' ['*']='$v' ['[x]']='x y')
declare -p names
