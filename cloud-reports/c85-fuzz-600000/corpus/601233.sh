x=by
if [[ -n $x ]]; then
  {
    for ((i=1;i<=3;i++)); do
      for j in a b; do
        if (( i > 1 )); then break 2; fi
        outer() {
          local x=$1
          inner() {
            local x=$1
            case "$x" in
              a*)
                (( n+=1 ))
                printf '%s\n' "7:$x" >&2
                (exit 7)
              ;;
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            return 3
          }
          inner b
          echo "fn:$?:$x"
        }
        outer "$x" b
        x+=a
      done
    done
  } >>out 2>&1
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
