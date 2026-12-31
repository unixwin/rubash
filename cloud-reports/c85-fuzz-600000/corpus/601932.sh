x=by
if [[ $x = a* ]]; then
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      v=$(
        for i in 1 2 3; do
          if (( i == 2 )); then continue; fi
          (( n+=1 ))
          printf '%s ' "83:$x:$i:$j"
          (exit 3)
          x+=a
        done
      )
      echo "sub:$?:$v"
      return "$?"
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer ab "$x"
else
  echo "no:$x"
fi
