inspect() { [[ -p $1 ]] && printf pipe; [[ -L $1 ]] && printf link; [[ -f $1 ]] && printf regular; }
inspect <(:)
