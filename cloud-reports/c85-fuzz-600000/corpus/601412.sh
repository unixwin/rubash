x=ax
if [[ -n $x ]]; then
  for i in 1 2 3; do
    :
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          (( n+=1 ))
          printf '%s ' "74:$x:$i:$j"
          (exit 2)
        } 2>out
        echo "fd:$?"
        cat out
        return 3
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer "$x" b
    if [[ $x = b* ]]; then continue; fi
  done
else
  echo "no:$x"
fi
