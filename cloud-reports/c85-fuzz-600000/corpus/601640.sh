x=ax
trap 'echo "ERR:$?:$x" >&2' ERR
for ((i=1;i<=2;i++)); do
  for j in a b; do
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          (
            case "$x" in
              a*)
                {
                  read -r v
                  x+=z
                  printf '%s\n' "92:$?:$x" >&2
                  (( n % 2 ))
                } 3>out 2>&1 >&3 <<<"in-$x"
                echo "fd:$?"
                while IFS= read -r v; do echo "file:$v"; done <out
              ;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
            exit 3
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        return 3
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    if [[ $x = b* ]]; then break 2; fi
    x+=a
  done
done
trap - ERR
