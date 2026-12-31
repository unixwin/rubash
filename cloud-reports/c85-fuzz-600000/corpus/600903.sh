x=b
trap 'echo "RETURN:$?:$x"' RETURN
for ((i=1;i<=3;i++)); do
  outer() {
    local x=$1
    inner() {
      local v=$x
      v=$(
        if [[ -n $x ]]; then
          printf '%s ' "76:$x"
          (( n % 2 ))
        else
          echo "no:$x"
        fi
      )
      echo "sub:$?:$v"
    }
    ! inner a "$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
  if (( i > 1 )); then continue; fi
  x+=a
done
trap - RETURN
