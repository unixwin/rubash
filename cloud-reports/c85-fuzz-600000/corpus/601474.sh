x=b
for i in 1 2 3; do
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        if [[ $x = a* ]]; then
          (( n+=1 ))
          printf '%s\0' "12:$x:$1:$#"
          false
        else
          echo "no:$x"
        fi
        return "$?"
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer a b
  } >out 2>&1
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  if (( i > 1 )); then break; fi
  :
done
exit "$?"
