x=by
{
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  if [[ $x = a* ]]; then
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          for j in a b; do
            if (( i == 2 )); then break 2; fi
            x+=z
            printf '%s ' "71:$x:$v"
            :
            echo "iter:$?:$i"
          done
        done
        return 0
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer ab "$x"
  else
    echo "no:$x"
  fi
  trap - RETURN
} >out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
