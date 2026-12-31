x=a
i=0
while (( i < 3 )); do
  (( ++i ))
  :
  case "$x" in
    a*)
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      (
        (
          [[ -n $x ]] && {
            (( n+=1 ))
            printf '%s\n' "73:$x:$v"
            (( n % 2 ))
          } || echo "fallback:$?"
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
      trap - RETURN
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  if (( i > 1 )); then break; fi
done
