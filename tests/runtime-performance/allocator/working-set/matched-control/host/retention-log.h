#pragma once
#include <stdint.h>
#include <stdio.h>
namespace AluminosRetention12 {
// Output adapter only: identical textual prefix/field encoding, Linux stdio sink.
class Log {
 const char *prefix;
 char data[1024]{};size_t count=0;
 void byte(char c){if(count+1<sizeof(data))data[count++]=c;}
 void text(const char *s){while(*s)byte(*s++);}
public:
 explicit Log(const char *p):prefix(p){text(prefix);}
 void field(const char *name,uint64_t value){byte(' ');text(name);byte('=');char digits[20];size_t used=0;do{digits[used++]=char('0'+value%10);value/=10;}while(value);while(used)byte(digits[--used]);}
 void emit(){byte('\n');fwrite(data,1,count,stdout);fflush(stdout);}
};
}
