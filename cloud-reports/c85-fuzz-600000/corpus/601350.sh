x=by
for ((i=1;i<=3;i++)); do
  x+=a
  {
    outer() {
      local x=$1
      inner() {
        local x=$1
        case "$x" in
          a*)
            ! false && {
              v=$(
                (( n+=1 ))
                printf '%s\n' "42:$x:$i:$j"
                (( n % 2 ))
              )
              echo "sub:$?:$v"
            } || echo "fallback:$?"
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        return "$?"
      }
      inner "$@"
      echo "fn:$?:$x"
    }
    outer "$x" b
  } &>out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  if (( i == 2 )); then continue; fi
done
exit "$?"
