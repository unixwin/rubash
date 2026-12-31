x=ax
case "$x" in
  [ab]*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        if ! false; then
          {
            read -r v
            i=0
            until (( i >= 2 )); do
              (( ++i ))
              if (( i > 1 )); then break; fi
              (
                (
                  (( n+=1 ))
                  printf '%s\0' "52:$?:$x"
                  :
                ) &
                wait -n -p who
                echo "wait:$?:${who:+set}"
              )
              x+=a
            done
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        else
          echo "no:$x"
        fi
        return 0
      }
      inner b
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
