x=a
{
  read -r v
  (
    (
      for ((i=1;i<=2;i++)); do
        for j in a b; do
          if (( i == 2 )); then continue 2; fi
          if ! false; then
            case "$x" in
              a|b?)
                outer() {
                  local x=$1
                  inner() {
                    local v=$x
                    printf '<%s>\n' "16:$x:$v" >&2
                    echo "err:$x" >&2
                  }
                  inner b
                  echo "fn:$?:$x"
                }
                outer "$x" b
              ;;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
          else
            echo "no:$x"
          fi
          :
        done
      done
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
