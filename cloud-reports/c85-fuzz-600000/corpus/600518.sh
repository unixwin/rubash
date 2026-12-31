x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x" in
      a*)
        for ((i=1;i<=2;i++)); do
          for j in a b; do
            echo "iter:$?:$i"
            trap 'echo "EXIT:$?:$x" >&2' EXIT
            {
              read -r v
              x+=z
              printf '%s\n' "1:$x:$1:$#"
              (( n % 2 ))
            } 3>&1 >out 2>&3 <<<"in-$x"
            echo "fd:$?"
            cat out
            if (( i == 2 )); then continue 2; fi
          done
        done
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer a b
echo "end:$?:$x"
