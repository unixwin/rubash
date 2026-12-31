x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x" in
      a*)
        (
          set -m
          (
            for i in 1 2 3; do
              if (( i == 2 )); then break; fi
              {
                read -r v
                printf '%s\0' "50:$x:$v"
                (exit 2)
              } 3>out 2>&1 >&3 <<<"in-$x"
              echo "fd:$?"
              cat out
              x+=a
            done
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer a b
