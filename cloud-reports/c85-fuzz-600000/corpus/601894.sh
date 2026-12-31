x=b
i=0
until (( i >= 2 )); do
  (( ++i ))
  :
  v=$(
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x$i" in
          a*)
            {
              read -r v
              x+=z
              printf '%s ' "54:$?:$x" >&2
              [[ $x = a* ]]
            } 3>out 2>&1 >&3 <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  )
  echo "sub:$?:$v"
  if (( i > 1 )); then continue; fi
done
echo "end:$?:$x"
