#!/usr/bin/env python3
"""Deterministic mutation controls; execute on an isolated Spark host."""
import copy
import hashlib
import sys
sys.dont_write_bytecode=True
import unittest
from package import CHANGES, validate_members, validate_rows
from prepare import TRANSFORMS, command_from_original, elf, transform, validate_target
from pathlib import Path

class CapacityProofs(unittest.TestCase):
    def test_only_two_named_inputs_may_change_with_exact_order_and_kind(self):
        base=[dict(name=name,kind='archive',sha256=hashlib.sha256(name.encode()).hexdigest()) for name in (*CHANGES,'liblagom-web.a','liblagom-js.a','libskia-raster-fonts.a')]
        valid=[dict(row,sha256='a'*64) if row['name'] in CHANGES else dict(row) for row in base]
        validate_rows(base,valid)
        variants=[base,valid[::-1],valid+[valid[0]],valid[:-1]]
        changed=copy.deepcopy(valid);changed[2]['sha256']='b'*64;variants.append(changed)
        changed=copy.deepcopy(valid);changed[0]['kind']='object';variants.append(changed)
        changed=copy.deepcopy(valid);changed[0]['name']='../entry.a';variants.append(changed)
        changed=copy.deepcopy(valid);changed[0]=base[0];variants.append(changed)
        for value in variants:
            with self.subTest(value=value),self.assertRaises(AssertionError):validate_rows(base,value)

    def test_exact_member_delta_retains_duplicate_occurrences_and_order(self):
        before=[dict(name='entry.o',sha256='old'),dict(name='same.o',sha256='one'),dict(name='same.o',sha256='two')]
        after=[dict(before[0],sha256='new'),*before[1:]]
        validate_members(before,after,'entry.o','new')
        variants=[before,after[::-1],after[:-1],after+[after[0]]]
        changed=copy.deepcopy(after);changed[2]['sha256']='other';variants.append(changed)
        for value in variants:
            with self.subTest(value=value),self.assertRaises(AssertionError):validate_members(before,value,'entry.o','new')
        with self.assertRaises(AssertionError):validate_members(before+[before[0]],after+[after[0]],'entry.o','new')
        with self.assertRaises(AssertionError):validate_members(before,after,'entry.o','wrong-object')

    def test_transforms_are_literal_single_occurrences_and_preserve_compatibility(self):
        for component,edits in TRANSFORMS.items():
            prefix='#include "compatibility.h"\n    AluminOSBrowser::configure_web_compatibility();\n' if component=='entry' else ''
            source=prefix+'\n'.join(old for old,_ in edits)
            actual=transform(component,source)
            for old,new in edits:
                self.assertEqual(source.count(old),1)
                if new:self.assertIn(new,actual)
            for old,_ in edits:
                with self.subTest(component=component,old=old),self.assertRaises(AssertionError):transform(component,source.replace(old,''))
                with self.subTest(component=component,duplicate=old),self.assertRaises(AssertionError):transform(component,source+'\n'+old)
            if component=='entry':
                self.assertIn('configure_web_compatibility();',actual)
                with self.assertRaises(AssertionError):transform(component,source.replace(prefix,''))

    def test_exact_command_derivation_retains_all_pinned_flags(self):
        sdk=Path('/sdk');compiler=sdk/'host/usr/lib/llvm-19/bin/clang++'
        original=[str(compiler),'--target=x86_64-unknown-aluminos','-ffreestanding','-mno-red-zone','-mcmodel=kernel','-march=x86-64','-O3','-c','/old.cpp','-o','/old.o']
        actual=command_from_original(sdk,'entry',Path('/new/entry.cpp'),Path('/new/entry.o'),original)
        self.assertEqual(actual[-4:],['-c','/new/entry.cpp','-o','/new/entry.o'])
        self.assertIn('-O3',actual)
        self.assertEqual(actual[1:3],['-I/sdk/build/x86_64-browser-system-input-02/source/Libraries','-I/sdk/build/x86_64-browser-system-input-02/source/Libraries/AluminOSBrowser/include'])
        changed=original[:];changed[0]='/wrong/compiler'
        with self.assertRaises(AssertionError):command_from_original(sdk,'entry',Path('/new/entry.cpp'),Path('/new/entry.o'),changed)

    def test_elf_and_target_reject_other_machine_or_abi(self):
        data=bytearray(64);data[:6]=b'\x7fELF\x02\x01';data[16:20]=b'\x01\0\x3e\0';elf(data)
        for index,value in [(0,0),(4,1),(5,2),(16,2),(18,183)]:
            changed=bytearray(data);changed[index]=value
            with self.subTest(index=index),self.assertRaises(AssertionError):elf(changed)
        args=['clang++','--target=x86_64-unknown-aluminos','-ffreestanding','-mno-red-zone','-mcmodel=kernel','-march=x86-64']
        validate_target(args)
        for value in [args+['--target=aarch64-unknown-aluminos'],args+['-Wl,--wrap,foo'],args[:-1],args[0:1]+args[2:]]:
            with self.subTest(value=value),self.assertRaises(AssertionError):validate_target(value)

if __name__=='__main__':unittest.main()
