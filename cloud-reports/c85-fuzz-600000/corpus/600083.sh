x=a
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
(
  (
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        case "$x" in
          a*|b*)
            (( n+=1 ))
            printf '%s\n' "87:$x:$v"
            (( n % 2 ))
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        if [[ $x = b* ]]; then continue 2; fi
        x+=a
      done
    done
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
trap - RETURN
echo "end:$?:$x"
