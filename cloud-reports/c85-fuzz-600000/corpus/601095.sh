x=ab
{
  v=$(
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      if (( i > 1 )); then continue; fi
      case "$x" in
        a*|b*)
          [[ -n $x ]] && {
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                (( n+=1 ))
                printf '%s\n' "4:$x:$i:$j" >&2
                (exit 4)
              }
              ! inner a "$x"
              echo "fn:$?:$x"
            }
            outer "$x" b
          } || echo "fallback:$?"
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      :
    done
  )
  echo "sub:$?:$v"
} 2>&1 >out
echo "fd:$?"
cat out
